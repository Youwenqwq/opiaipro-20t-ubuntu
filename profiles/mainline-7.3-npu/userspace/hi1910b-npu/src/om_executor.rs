//! Userspace Ascend 310B1 `.om` executor over `/dev/hi1910b-npu`.
//!
//! Mirrors `tools/npu/om/om_executor.py`:
//! - registers the packed TBE `.text`/`.rodata` code image read-only,
//! - allocates one flat model memory buffer (feature-map/workspace + weights),
//!   loads `WEIGHTS_DATA` in 16 MiB chunks and registers it RW (`flags = 1`),
//! - patches 64-bit pointer arguments via `NpuRegReloc` entries against the
//!   registered model memory handle (`h_mem`),
//! - submits 64-deep pipelined batches and recovers from `-EPROTO` via
//!   `HI1910B_NPU_RESET`.

use crate::abi::{NpuRegReloc, HI1910B_NPU_EXT_BUFFER_WRITE, HI1910B_NPU_MAX_INFLIGHT};
use crate::device::{BatchStats, NpuBuffer, NpuContext, NpuError, SubmitJob, DEFAULT_DEVICE_PATH};
use crate::om_parser::{KernelImage, KernelTask, OmModel, OmError, TensorInfo, parse_om};
use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

const WEIGHT_CHUNK_SIZE: u64 = 16 * 1024 * 1024;
const MAX_EPROTO_RECOVERIES: usize = 2;

impl From<OmError> for NpuError {
    fn from(e: OmError) -> Self {
        NpuError::Message(e.0)
    }
}

#[derive(Debug)]
pub struct PreparedTask {
    pub entry_offset: u32,
    pub args: Vec<u8>,
    pub relocs: Vec<NpuRegReloc>,
    pub block_dim: u32,
}

/// Build `PreparedTask` entries for a task list, translating every 8-byte-aligned
/// argument word inside `[base_addr, base_addr + total_mem_size)` into a
/// `(arg_offset, h_mem, addr - base_addr)` relocation.
pub fn prepare_tasks(
    tasks: &[KernelTask],
    kernels: &HashMap<String, KernelImage>,
    base_addr: u64,
    total_mem_size: u64,
    h_mem: u32,
    max_relocs: usize,
) -> Result<Vec<PreparedTask>, NpuError> {
    let end = base_addr.saturating_add(total_mem_size);
    let mut prepared = Vec::with_capacity(tasks.len());
    for t in tasks {
        let kimg = kernels.get(&t.kernel_name).ok_or_else(|| {
            NpuError::Message(format!(
                "task_index={} (stream_id={}): missing TBE kernel {:?} for {:?}",
                t.task_index, t.stream_id, t.kernel_name, t.stub_func
            ))
        })?;
        if t.block_dim != 1 {
            return Err(NpuError::Message(format!(
                "task_index={} (stream_id={}): unsupported block_dim={} on {:?}",
                t.task_index, t.stream_id, t.block_dim, t.stub_func
            )));
        }
        let args = t.args.clone();
        let mut reloc_entries: Vec<(u32, u64)> = Vec::new();
        if args.len() >= 8 {
            for off in (0..=(args.len() - 8)).step_by(8) {
                let mut word = [0u8; 8];
                word.copy_from_slice(&args[off..off + 8]);
                let addr = u64::from_le_bytes(word);
                if base_addr <= addr && addr < end {
                    reloc_entries.push((off as u32, addr - base_addr));
                }
            }
        }
        if reloc_entries.len() > max_relocs {
            return Err(NpuError::Message(format!(
                "task {:?} (args_size={} / actual={} bytes) needs {} relocs > max_relocs {}",
                t.stub_func,
                t.args_size,
                t.args.len(),
                reloc_entries.len(),
                max_relocs
            )));
        }
        let relocs: Vec<NpuRegReloc> = reloc_entries
            .into_iter()
            .map(|(aoff, boff)| NpuRegReloc { arg_offset: aoff, handle: h_mem, buffer_offset: boff })
            .collect();
        prepared.push(PreparedTask {
            entry_offset: u32::try_from(kimg.entry_offset)
                .map_err(|_| NpuError::Message("entry_offset exceeds u32".into()))?,
            args,
            relocs,
            block_dim: t.block_dim as u32,
        });
    }
    Ok(prepared)
}

#[derive(Debug)]
pub struct RunStats {
    pub tasks: usize,
    pub elapsed_ms: f64,
    pub warnings: usize,
    pub resets: usize,
}

pub struct OmExecutor {
    pub model: OmModel,
    pub ctx: NpuContext,
    pub max_mem_bytes: u64,
    pub max_inflight: u32,
    pub max_relocs: u32,
    code_buf: NpuBuffer,
    mem_buf: NpuBuffer,
    prepared_cache: HashMap<usize, Vec<PreparedTask>>,
}

impl OmExecutor {
    pub fn open(model_path: impl AsRef<Path>, device: impl AsRef<Path>) -> Result<Self, NpuError> {
        let model = parse_om(model_path.as_ref())?;
        let ctx = if device.as_ref() == Path::new(DEFAULT_DEVICE_PATH) {
            NpuContext::open_default()?
        } else {
            NpuContext::open(device)?
        };

        let (max_mem_bytes, max_inflight, max_relocs) = match ctx.info() {
            Ok(info) => (
                info.max_mem_bytes,
                if info.max_inflight > 0 { info.max_inflight } else { 64 },
                if info.max_relocs > 0 { info.max_relocs as usize } else { 64 },
            ),
            Err(_) => (64u64 << 20, 64, 64),
        };

        let total_mem = model.total_mem_size().saturating_add(4095) & !4095u64;
        let code_len = model.code_image.len().max(4096) as u64;
        if total_mem.saturating_add(code_len) > max_mem_bytes {
            return Err(NpuError::Message(format!(
                "model needs {:.1} MiB but driver max_mem_bytes is {:.1} MiB",
                (total_mem + code_len) as f64 / (1u64 << 20) as f64,
                max_mem_bytes as f64 / (1u64 << 20) as f64
            )));
        }

        // Field drop order in Drop is mem_buf then code_buf (declared in that order below in Drop impl);
        // unregister buffers explicitly here on construction failure via RAII.
        let mut code_buf = NpuBuffer::register(&ctx, code_len as usize, 0)?;
        code_buf.write_at(0, &model.code_image)?;

        let mut mem_buf = NpuBuffer::register(&ctx, total_mem.max(4096) as usize, HI1910B_NPU_EXT_BUFFER_WRITE)?;
        let weight_rel_off = model.weight_addr.saturating_sub(model.base_addr);
        if model.weights_file_size > 0 {
            let mut f = File::open(&model.path)
                .map_err(|e| NpuError::Message(format!("open weights file {}: {e}", model.path.display())))?;
            f.seek(SeekFrom::Start(model.weights_file_offset))
                .map_err(|e| NpuError::Message(format!("seek WEIGHTS_DATA: {e}")))?;
            let mut buf = vec![0u8; WEIGHT_CHUNK_SIZE as usize];
            let mut rem = model.weights_file_size;
            let mut dst = usize::try_from(weight_rel_off)
                .map_err(|_| NpuError::Message("weight offset overflow".into()))?;
            while rem > 0 {
                let chunk = rem.min(WEIGHT_CHUNK_SIZE) as usize;
                f.read_exact(&mut buf[..chunk]).map_err(|e| {
                    if e.kind() == std::io::ErrorKind::UnexpectedEof {
                        NpuError::Message("short read on WEIGHTS_DATA".into())
                    } else {
                        NpuError::Message(format!("read WEIGHTS_DATA: {e}"))
                    }
                })?;
                mem_buf.write_at(dst, &buf[..chunk])?;
                dst += chunk;
                rem -= chunk as u64;
            }
        }

        Ok(Self {
            model,
            ctx,
            max_mem_bytes,
            max_inflight,
            max_relocs: max_relocs as u32,
            code_buf,
            mem_buf,
            prepared_cache: HashMap::new(),
        })
    }

    fn prepare_gear(&mut self, gear: usize) -> Result<(), NpuError> {
        if self.prepared_cache.contains_key(&gear) {
            return Ok(());
        }
        let tasks: &[KernelTask] = if !self.model.gears.is_empty() {
            self.model.gears.get(gear).map(|v| v.as_slice()).ok_or_else(|| {
                NpuError::Message(format!(
                    "gear {} out of range 0..{}",
                    gear,
                    self.model.gears.len().saturating_sub(1)
                ))
            })?
        } else {
            self.model.static_tasks.as_slice()
        };
        let prepared = prepare_tasks(
            tasks,
            &self.model.kernels,
            self.model.base_addr,
            self.model.total_mem_size(),
            self.mem_buf.handle(),
            self.max_relocs as usize,
        )?;
        self.prepared_cache.insert(gear, prepared);
        Ok(())
    }

    pub fn write_input(&mut self, name: &str, data: &[u8]) -> Result<(), NpuError> {
        let offset = self
            .model
            .inputs
            .iter()
            .find(|t| t.name == name)
            .map(|t| t.offset)
            .ok_or_else(|| NpuError::Message(format!("unknown input {name:?}")))?;
        let off = usize::try_from(offset)
            .map_err(|_| NpuError::Message("input offset overflow".into()))?;
        self.mem_buf.write_at(off, data)
    }

    pub fn read_output(&self, index: usize) -> Result<&[u8], NpuError> {
        self.output_bytes(index, None)
    }

    fn output_bytes(&self, index: usize, nbytes: Option<usize>) -> Result<&[u8], NpuError> {
        let out: &TensorInfo = self
            .model
            .outputs
            .get(index)
            .ok_or_else(|| NpuError::Message(format!("output index {index} out of range ({} outputs)", self.model.outputs.len())))?;
        let sz = nbytes.unwrap_or_else(|| out.nbytes());
        let start = usize::try_from(out.offset)
            .map_err(|_| NpuError::Message("output offset overflow".into()))?;
        let end = start
            .checked_add(sz)
            .ok_or_else(|| NpuError::Message("output range overflow".into()))?;
        self.mem_buf
            .as_slice()
            .get(start..end)
            .ok_or_else(|| NpuError::Message(format!("output {index} range {start}..{end} exceeds mapped buffer {}", self.mem_buf.len())))
    }

    /// Run `gear` once with warmup-independent pipelined batches. On `-EPROTO`
    /// (`-71`) from either ioctl/read or a completion record, issue
    /// `HI1910B_NPU_RESET` and retry the pass (up to 2 recoveries).
    pub fn run(&mut self, gear: usize, batch_size: usize, limit: usize) -> Result<RunStats, NpuError> {
        let mut recoveries = 0usize;
        loop {
            match self.run_once(gear, batch_size, limit) {
                Ok(mut st) => {
                    st.resets = recoveries;
                    return Ok(st);
                }
                Err(e) if e.is_eproto() && recoveries < MAX_EPROTO_RECOVERIES => {
                    recoveries += 1;
                    eprintln!(
                        "EPROTO fault ({e}); calling HI1910B_NPU_RESET (recovery {recoveries}/{MAX_EPROTO_RECOVERIES})"
                    );
                    self.ctx.reset()?;
                }
                Err(e) => return Err(e),
            }
        }
    }

    fn run_once(&mut self, gear: usize, batch_size: usize, limit: usize) -> Result<RunStats, NpuError> {
        self.prepare_gear(gear)?;
        let all = self.prepared_cache.get(&gear).map(|v| v.as_slice()).unwrap_or(&[]);
        let tasks = if limit > 0 { &all[..limit.min(all.len())] } else { all };
        let batch_size = batch_size.clamp(
            1,
            (self.max_inflight as usize).clamp(1, HI1910B_NPU_MAX_INFLIGHT as usize),
        );

        let mut warnings = 0usize;
        let mut count = 0usize;
        let mut elapsed_ms = 0.0f64;
        for chunk in tasks.chunks(batch_size) {
            let jobs: Vec<SubmitJob<'_>> = chunk
                .iter()
                .map(|t| SubmitJob {
                    code_handle: self.code_buf.handle(),
                    entry_offset: t.entry_offset,
                    args: &t.args,
                    relocs: &t.relocs,
                    blocks: t.block_dim,
                })
                .collect();
            let BatchStats { count: c, elapsed_ms: ms, warnings: w } =
                self.ctx.submit_batch(&jobs, batch_size)?;
            count += c;
            elapsed_ms += ms;
            warnings += w;
        }
        Ok(RunStats { tasks: count, elapsed_ms, warnings, resets: 0 })
    }

}

#[cfg(test)]
mod tests {
    use super::*;

    fn kernels() -> HashMap<String, KernelImage> {
        let mut m = HashMap::new();
        m.insert(
            "k1".into(),
            KernelImage { name: "k1".into(), entry_offset: 128, image_size: 256, text_size: 256, has_rodata: false },
        );
        m
    }

    fn kt(name: &str, block_dim: u64, words: &[u64]) -> KernelTask {
        let mut args = Vec::new();
        for w in words {
            args.extend_from_slice(&w.to_le_bytes());
        }
        KernelTask {
            task_index: 0,
            stream_id: 0,
            stub_func: "stub".into(),
            kernel_name: name.into(),
            block_dim,
            args_size: args.len() as u64,
            args,
        }
    }

    #[test]
    fn reloc_scan_picks_only_model_memory_pointers() {
        let base = 0x8000_0000u64;
        let total = 0x1000_0000u64;
        let words = [
            base,                    // start of model mem -> relocate to 0
            base + total - 8,        // last valid u64 -> relocate
            base + total,            // end -> NOT relocate
            0x1234_5678_9abc_def0,   // arbitrary device/const -> NOT relocate
            base + 0x1234,           // unaligned buffer offset is allowed (aligned arg_offset)
            base - 1,                // below base -> NOT relocate
        ];
        let out = prepare_tasks(&[kt("k1", 1, &words)], &kernels(), base, total, 7, 64).unwrap();
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].entry_offset, 128);
        assert_eq!(out[0].relocs.len(), 3);
        assert_eq!(out[0].relocs[0].arg_offset, 0);
        assert_eq!(out[0].relocs[0].buffer_offset, 0);
        assert_eq!(out[0].relocs[1].arg_offset, 8);
        assert_eq!(out[0].relocs[1].buffer_offset, total - 8);
        assert_eq!(out[0].relocs[2].arg_offset, 32);
        assert_eq!(out[0].relocs[2].handle, 7);
    }

    #[test]
    fn prepare_tasks_rejects_bad_kernels_blocks_and_reloc_overflow() {
        let base = 0x8000_0000u64;
        assert!(prepare_tasks(&[kt("missing", 1, &[])], &kernels(), base, 4096, 1, 64).is_err());
        assert!(prepare_tasks(&[kt("k1", 2, &[])], &kernels(), base, 4096, 1, 64).is_err());

        let words: Vec<u64> = (0..5).map(|i| base + i * 8).collect();
        let err = prepare_tasks(&[kt("k1", 1, &words)], &kernels(), base, 4096, 1, 4).unwrap_err();
        assert!(err.to_string().contains("relocs"));
    }

    #[test]
    fn short_args_are_safe() {
        let mut t = kt("k1", 1, &[]);
        t.args = vec![0u8; 7]; // len < 8 -> 0 relocations, no panic
        let out = prepare_tasks(&[t], &kernels(), 0x8000_0000, 4096, 1, 64).unwrap();
        assert_eq!(out[0].args.len(), 7);
        assert!(out[0].relocs.is_empty());
    }
}
