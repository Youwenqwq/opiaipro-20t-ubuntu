//! Safe RAII wrappers over `/dev/hi1910b-npu` and thin POSIX FFI.
//!
//! No external crates: only `std` and direct `extern "C"` bindings to
//! `open`, `close`, `read`, `ioctl`, `mmap`, `munmap`, `poll`, `__errno_location`.

use crate::abi::{
    NpuCompletion, NpuCtxInfo, NpuInfo, NpuRegBuf, NpuRegReloc, NpuReset, NpuSubmit, NpuUnregBuf,
    HI1910B_NPU_COMPLETION_WARNING, HI1910B_NPU_GET_CTX_INFO, HI1910B_NPU_GET_INFO,
    HI1910B_NPU_MAX_INFLIGHT, HI1910B_NPU_REGISTER_BUFFER, HI1910B_NPU_RESET,
    HI1910B_NPU_SUBMIT, HI1910B_NPU_UNREGISTER_BUFFER,
};
use core::ffi::{c_char, c_int, c_short, c_ulong, c_void};
use std::ffi::CString;
use std::fmt;
use std::mem::size_of;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::ptr;
use std::sync::Arc;
use std::time::Instant;

pub const DEFAULT_DEVICE_PATH: &str = "/dev/hi1910b-npu";
pub const EINTR: i32 = 4;
pub const EAGAIN: i32 = 11;
pub const EPROTO: i32 = 71;
const PAGE_SIZE: usize = 4096;

const O_RDWR: c_int = 0o2;
const PROT_READ: c_int = 0x1;
const PROT_WRITE: c_int = 0x2;
const MAP_PRIVATE: c_int = 0x02;
const MAP_ANONYMOUS: c_int = 0x20;
const POLLIN: c_short = 0x001;
const POLLERR: c_short = 0x008;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct PollFd {
    pub fd: c_int,
    pub events: c_short,
    pub revents: c_short,
}

extern "C" {
    fn open(pathname: *const c_char, flags: c_int, ...) -> c_int;
    fn close(fd: c_int) -> c_int;
    fn read(fd: c_int, buf: *mut c_void, count: usize) -> isize;
    fn ioctl(fd: c_int, request: c_ulong, ...) -> c_int;
    fn mmap(
        addr: *mut c_void,
        length: usize,
        prot: c_int,
        flags: c_int,
        fd: c_int,
        offset: i64,
    ) -> *mut c_void;
    fn munmap(addr: *mut c_void, length: usize) -> c_int;
    fn poll(fds: *mut PollFd, nfds: usize, timeout: c_int) -> c_int;
    fn __errno_location() -> *mut c_int;
}

#[inline]
fn errno() -> i32 {
    // SAFETY: `__errno_location` always returns a valid thread-local pointer.
    unsafe { *__errno_location() }
}

#[derive(Debug)]
pub enum NpuError {
    Os { op: &'static str, errno: i32 },
    Completion { result: i32, cqe_status: u32, flags: u32 },
    Message(String),
}

impl NpuError {
    /// True for `-EPROTO` from ioctl/read or a `-EPROTO` completion result.
    pub fn is_eproto(&self) -> bool {
        match self {
            NpuError::Os { errno, .. } => *errno == EPROTO,
            NpuError::Completion { result, .. } => *result == -EPROTO,
            NpuError::Message(_) => false,
        }
    }
}

impl fmt::Display for NpuError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NpuError::Os { op, errno } => {
                write!(f, "{} failed: {} (errno={errno})", op, std::io::Error::from_raw_os_error(*errno))
            }
            NpuError::Completion { result, cqe_status, flags } => write!(
                f,
                "NPU execution failed: result={} (errno={}) cqe_status={:#x} flags={:#x}",
                result,
                -result,
                cqe_status,
                flags
            ),
            NpuError::Message(msg) => f.write_str(msg),
        }
    }
}

impl std::error::Error for NpuError {}

impl From<std::io::Error> for NpuError {
    fn from(e: std::io::Error) -> Self {
        match e.raw_os_error() {
            Some(err) => NpuError::Os { op: "io", errno: err },
            None => NpuError::Message(e.to_string()),
        }
    }
}

pub type Result<T, E = NpuError> = std::result::Result<T, E>;

fn os_err(op: &'static str) -> NpuError {
    NpuError::Os { op, errno: errno() }
}

unsafe fn ioctl_mut<T>(fd: c_int, request: usize, value: &mut T, op: &'static str) -> Result<()> {
    loop {
        // SAFETY: `fd` is an open NPU fd and `value` points to a live `T` matching `request`.
        let rc = unsafe { ioctl(fd, request as c_ulong, value as *mut T as *mut c_void) };
        if rc >= 0 {
            return Ok(());
        }
        let err = errno();
        if err == EINTR {
            continue;
        }
        return Err(NpuError::Os { op, errno: err });
    }
}

struct SharedFd(c_int);

impl Drop for SharedFd {
    fn drop(&mut self) {
        // SAFETY: `self.0` is an owned fd closed exactly once here.
        unsafe { close(self.0) };
    }
}

pub struct NpuContext {
    fd: Arc<SharedFd>,
    max_inflight: u32,
}

impl NpuContext {
    pub fn open_default() -> Result<Self> {
        Self::open(DEFAULT_DEVICE_PATH)
    }

    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let cpath = CString::new(path.as_ref().as_os_str().as_bytes())
            .map_err(|_| NpuError::Message("device path contains NUL byte".into()))?;
        // SAFETY: valid NUL-terminated path, `O_RDWR` needs no mode argument.
        let raw = unsafe { open(cpath.as_ptr(), O_RDWR) };
        if raw < 0 {
            return Err(os_err("open(/dev/hi1910b-npu)"));
        }
        let mut ctx = NpuContext { fd: Arc::new(SharedFd(raw)), max_inflight: HI1910B_NPU_MAX_INFLIGHT };
        if let Ok(info) = ctx.info() {
            if info.max_inflight > 0 {
                ctx.max_inflight = info.max_inflight.min(HI1910B_NPU_MAX_INFLIGHT);
            }
        }
        Ok(ctx)
    }

    pub fn info(&self) -> Result<NpuInfo> {
        let mut info = NpuInfo::default();
        // SAFETY: valid fd and pointer to `NpuInfo`.
        unsafe { ioctl_mut(self.fd.0, HI1910B_NPU_GET_INFO, &mut info, "HI1910B_NPU_GET_INFO") }?;
        Ok(info)
    }

    pub fn ctx_info(&self) -> Result<NpuCtxInfo> {
        let mut info = NpuCtxInfo::default();
        // SAFETY: valid fd and pointer to `NpuCtxInfo`.
        unsafe { ioctl_mut(self.fd.0, HI1910B_NPU_GET_CTX_INFO, &mut info, "HI1910B_NPU_GET_CTX_INFO") }?;
        Ok(info)
    }

    /// Drain any queued completion reports (without blocking) so kernel
    /// `ctx->rep_count` / `ctx->inflight` are clean before RESET.
    fn drain_reports(&self) {
        let mut raw = [0u8; (HI1910B_NPU_MAX_INFLIGHT as usize) * size_of::<NpuCompletion>()];
        for _ in 0..128 {
            let mut pfd = PollFd { fd: self.fd.0, events: POLLIN, revents: 0 };
            // SAFETY: valid 1-element pollfd; timeout=0 is non-blocking.
            let prc = unsafe { poll(&mut pfd, 1, 0) };
            if prc <= 0 || pfd.revents & POLLIN == 0 {
                break;
            }
            // SAFETY: `raw` is valid and writable for `raw.len()` bytes.
            let rn = unsafe { read(self.fd.0, raw.as_mut_ptr() as *mut c_void, raw.len()) };
            if rn <= 0 {
                if rn < 0 && errno() == EINTR {
                    continue;
                }
                break;
            }
        }
    }

    pub fn reset(&self) -> Result<()> {
        self.drain_reports();
        let mut reset = NpuReset { flags: 0, reserved: 0 };
        // SAFETY: valid fd and pointer to `NpuReset`.
        unsafe { ioctl_mut(self.fd.0, HI1910B_NPU_RESET, &mut reset, "HI1910B_NPU_RESET") }
    }

    fn register_buffer(&self, ptr_addr: *mut u8, map_len: usize, flags: u32) -> Result<u32> {
        let mut req = NpuRegBuf {
            user_ptr: ptr_addr as usize as u64,
            size: map_len as u64,
            flags,
            handle: 0,
        };
        // SAFETY: valid fd and pointer to `NpuRegBuf`.
        unsafe { ioctl_mut(self.fd.0, HI1910B_NPU_REGISTER_BUFFER, &mut req, "HI1910B_NPU_REGISTER_BUFFER") }?;
        Ok(req.handle)
    }

    fn submit_one(&self, job: &SubmitJob<'_>) -> Result<u64> {
        let mut req = NpuSubmit {
            code_handle: job.code_handle,
            entry_offset: job.entry_offset,
            args_ptr: job.args.as_ptr() as usize as u64,
            relocs_ptr: if job.relocs.is_empty() { 0 } else { job.relocs.as_ptr() as usize as u64 },
            args_size: u32::try_from(job.args.len())
                .map_err(|_| NpuError::Message("args buffer exceeds u32".into()))?,
            reloc_count: u32::try_from(job.relocs.len())
                .map_err(|_| NpuError::Message("reloc count exceeds u32".into()))?,
            stack_size: 0,
            blocks: job.blocks,
            flags: 0,
            reserved: 0,
            cookie: 0,
        };
        // Kernel copies `args` and `relocs` synchronously during the ioctl.
        // SAFETY: valid fd; `job.args` and `job.relocs` live through this call.
        unsafe { ioctl_mut(self.fd.0, HI1910B_NPU_SUBMIT, &mut req, "HI1910B_NPU_SUBMIT") }?;
        Ok(req.cookie)
    }

    fn drain_completions(&self, expected: &[u64], timeout_ms: i32) -> Result<usize> {
        if expected.is_empty() {
            return Ok(0);
        }
        let rec_size = size_of::<NpuCompletion>();
        let max_read = (expected.len().min(HI1910B_NPU_MAX_INFLIGHT as usize)) * rec_size;
        let mut raw = vec![0u8; max_read];
        let mut warnings = 0usize;
        let mut got = 0usize;

        while got < expected.len() {
            let mut pfd = PollFd { fd: self.fd.0, events: POLLIN | POLLERR, revents: 0 };
            // SAFETY: `pfd` is a valid 1-element pollfd array for the duration of `poll`.
            let prc = unsafe { poll(&mut pfd, 1, timeout_ms) };
            if prc < 0 {
                let err = errno();
                if err == EINTR {
                    continue;
                }
                return Err(NpuError::Os { op: "poll", errno: err });
            }
            if prc == 0 {
                return Err(NpuError::Message(format!(
                    "NPU completion timeout ({}/{})",
                    got,
                    expected.len()
                )));
            }
            // On POLLERR, `read` still returns queued error completions or the sticky queue errno.
            let want_bytes = ((expected.len() - got) * rec_size).min(max_read);
            // SAFETY: `raw` is valid and writable for `want_bytes` bytes.
            let rn = unsafe { read(self.fd.0, raw.as_mut_ptr() as *mut c_void, want_bytes) };
            if rn < 0 {
                let err = errno();
                if err == EINTR || err == EAGAIN {
                    continue;
                }
                return Err(NpuError::Os { op: "read", errno: err });
            }
            if rn == 0 {
                return Err(NpuError::Message("unexpected EOF on NPU device read".into()));
            }
            let rn = rn as usize;
            if rn % rec_size != 0 {
                return Err(NpuError::Message(format!(
                    "partial completion record from read: {rn} bytes (record size {rec_size})"
                )));
            }
            for rec in raw[..rn].chunks_exact(rec_size) {
                if got >= expected.len() {
                    break;
                }
                let cookie = u64::from_le_bytes(rec[0..8].try_into().unwrap());
                let result = i32::from_le_bytes(rec[8..12].try_into().unwrap());
                let cqe_status = u32::from_le_bytes(rec[12..16].try_into().unwrap());
                let flags = u32::from_le_bytes(rec[16..20].try_into().unwrap());
                if cookie != expected[got] {
                    return Err(NpuError::Message(format!(
                        "cookie mismatch: expected {}, got {cookie}",
                        expected[got]
                    )));
                }
                if result != 0 {
                    return Err(NpuError::Completion { result, cqe_status, flags });
                }
                if flags & HI1910B_NPU_COMPLETION_WARNING != 0 {
                    warnings += 1;
                }
                got += 1;
            }
        }
        Ok(warnings)
    }

    /// Submit a list of jobs in pipelined batches of at most `batch_size` (clamped
    /// to the 64-deep hardware in-flight limit), draining each batch with
    /// `poll()` + `read()` before queuing the next one.
    pub fn submit_batch(&self, jobs: &[SubmitJob<'_>], batch_size: usize) -> Result<BatchStats> {
        const TIMEOUT_MS: i32 = 30_000;
        let max_batch = (self.max_inflight as usize).clamp(1, HI1910B_NPU_MAX_INFLIGHT as usize);
        let batch_size = batch_size.clamp(1, max_batch);
        let mut warnings = 0usize;
        let mut count = 0usize;
        let t0 = Instant::now();
        for chunk in jobs.chunks(batch_size) {
            let mut cookies = Vec::with_capacity(chunk.len());
            for job in chunk {
                cookies.push(self.submit_one(job)?);
            }
            warnings += self.drain_completions(&cookies, TIMEOUT_MS)?;
            count += chunk.len();
        }
        Ok(BatchStats { count, elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0, warnings })
    }
}

pub struct BatchStats {
    pub count: usize,
    pub elapsed_ms: f64,
    pub warnings: usize,
}

pub struct SubmitJob<'a> {
    pub code_handle: u32,
    pub entry_offset: u32,
    pub args: &'a [u8],
    pub relocs: &'a [NpuRegReloc],
    pub blocks: u32,
}

/// Page-aligned anonymous mmap registered with `HI1910B_NPU_REGISTER_BUFFER`.
///
/// Drop unregisters the buffer (while the shared fd is still open) and unmaps.
pub struct NpuBuffer {
    fd: Arc<SharedFd>,
    ptr: *mut u8,
    map_len: usize,
    handle: u32,
}

impl NpuBuffer {
    pub fn register(ctx: &NpuContext, size: usize, flags: u32) -> Result<Self> {
        let map_len = size
            .max(1)
            .checked_add(PAGE_SIZE - 1)
            .map(|v| v & !(PAGE_SIZE - 1))
            .ok_or_else(|| NpuError::Message("buffer size overflow".into()))?;
        // SAFETY: anonymous private mapping, `fd = -1`, `offset = 0`.
        let raw = unsafe {
            mmap(
                ptr::null_mut(),
                map_len,
                PROT_READ | PROT_WRITE,
                MAP_PRIVATE | MAP_ANONYMOUS,
                -1,
                0,
            )
        };
        if raw as isize == -1 {
            return Err(os_err("mmap(anonymous)"));
        }
        let ptr = raw as *mut u8;
        match ctx.register_buffer(ptr, map_len, flags) {
            Ok(handle) => Ok(NpuBuffer { fd: Arc::clone(&ctx.fd), ptr, map_len, handle }),
            Err(e) => {
                // SAFETY: mapping was just created with `map_len` bytes at `ptr`.
                unsafe { munmap(ptr as *mut c_void, map_len) };
                Err(e)
            }
        }
    }

    pub fn handle(&self) -> u32 {
        self.handle
    }

    pub fn len(&self) -> usize {
        self.map_len
    }

    pub fn as_slice(&self) -> &[u8] {
        // SAFETY: `ptr` is a live mapping of `map_len` bytes owned by `self`.
        unsafe { core::slice::from_raw_parts(self.ptr, self.map_len) }
    }

    pub fn as_mut_slice(&mut self) -> &mut [u8] {
        // SAFETY: `&mut self` guarantees exclusive access to the mapping.
        unsafe { core::slice::from_raw_parts_mut(self.ptr, self.map_len) }
    }

    pub fn write_at(&mut self, offset: usize, data: &[u8]) -> Result<()> {
        let end = offset
            .checked_add(data.len())
            .ok_or_else(|| NpuError::Message("buffer write offset overflow".into()))?;
        if end > self.map_len {
            return Err(NpuError::Message(format!(
                "buffer write out of bounds: offset={offset} len={} mapped={}",
                data.len(),
                self.map_len
            )));
        }
        self.as_mut_slice()[offset..end].copy_from_slice(data);
        Ok(())
    }
}

impl Drop for NpuBuffer {
    fn drop(&mut self) {
        let mut unreg = NpuUnregBuf { handle: self.handle, reserved: 0 };
        // SAFETY: unregister on this fd (kept alive by `self.fd` Arc); ignore errors in Drop.
        unsafe {
            let _ = ioctl_mut(self.fd.0, HI1910B_NPU_UNREGISTER_BUFFER, &mut unreg, "HI1910B_NPU_UNREGISTER_BUFFER");
            munmap(self.ptr as *mut c_void, self.map_len);
        }
    }
}
