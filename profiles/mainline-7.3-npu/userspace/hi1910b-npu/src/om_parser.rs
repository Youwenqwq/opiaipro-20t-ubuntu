//! Zero-dependency Ascend 310B1 `.om` (IMOD) parser and TBE ELF extractor.
//!
//! Mirrors `tools/npu/om/om_parser.py` tag-for-tag and partition-for-partition,
//! with full bounds checking (corrupt/truncated files return `Err`, never panic).

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

pub const PART_MODEL_DEF: u64 = 0;
pub const PART_WEIGHTS_DATA: u64 = 1;
pub const PART_TASK_INFO: u64 = 2;
pub const PART_TBE_KERNELS: u64 = 3;
#[allow(dead_code)]
pub const PART_INOUT_META: u64 = 8;

pub const TASK_KERNEL: u64 = 0;
#[allow(dead_code)]
pub const TASK_EVENT_RECORD: u64 = 1;
#[allow(dead_code)]
pub const TASK_EVENT_WAIT: u64 = 2;
#[allow(dead_code)]
pub const TASK_FUSION_START: u64 = 3;
#[allow(dead_code)]
pub const TASK_FUSION_END: u64 = 4;
#[allow(dead_code)]
pub const TASK_STREAM_ACTIVE: u64 = 8;
pub const TASK_LABEL_SET: u64 = 9;
pub const TASK_END_GRAPH: u64 = 19;
pub const TASK_LABEL_SWITCH: u64 = 23;
pub const TASK_LABEL_GOTO: u64 = 24;

const TBE_MAGIC: u32 = 0x5D77_6EFD;
const IMOD_HEADER_FIXED: u64 = 256 + 8;

#[derive(Debug)]
pub struct OmError(pub String);

impl fmt::Display for OmError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for OmError {}

impl From<std::io::Error> for OmError {
    fn from(e: std::io::Error) -> Self {
        OmError(e.to_string())
    }
}

pub type Result<T, E = OmError> = std::result::Result<T, E>;

pub fn dtype_name(dtype_id: u64) -> String {
    match dtype_id {
        0 | 1 => "DT_FLOAT".into(),
        2 => "DT_FLOAT16".into(),
        3 => "DT_INT8".into(),
        4 | 7 => "DT_INT32".into(),
        5 => "DT_UINT8".into(),
        6 => "DT_INT16".into(),
        8 => "DT_UINT16".into(),
        9 => "DT_INT64".into(),
        10 => "DT_UINT64".into(),
        11 => "DT_DOUBLE".into(),
        12 => "DT_BOOL".into(),
        other => format!("DT_{other}"),
    }
}

pub fn dtype_itemsize(dtype: &str) -> usize {
    match dtype {
        "DT_FLOAT" | "DT_INT32" => 4,
        "DT_FLOAT16" | "DT_INT16" | "DT_UINT16" => 2,
        "DT_INT8" | "DT_UINT8" | "DT_BOOL" => 1,
        "DT_INT64" | "DT_UINT64" | "DT_DOUBLE" => 8,
        _ => 4,
    }
}

#[derive(Debug, Clone)]
pub struct TensorInfo {
    pub name: String,
    pub offset: u64,
    pub dtype: String,
    pub shape: Vec<i64>,
}

impl TensorInfo {
    pub fn itemsize(&self) -> usize {
        dtype_itemsize(&self.dtype)
    }

    pub fn numel(&self) -> usize {
        let mut n: usize = 1;
        for &d in &self.shape {
            if d <= 0 {
                return 0;
            }
            match n.checked_mul(d as usize) {
                Some(v) => n = v,
                None => return 0,
            }
        }
        n
    }

    pub fn nbytes(&self) -> usize {
        self.numel().saturating_mul(self.itemsize())
    }
}

#[derive(Debug, Clone)]
pub struct KernelImage {
    pub name: String,
    pub entry_offset: usize,
    pub image_size: usize,
    pub text_size: usize,
    pub has_rodata: bool,
}

#[derive(Debug, Clone)]
pub struct KernelTask {
    pub task_index: usize,
    pub stream_id: u64,
    pub stub_func: String,
    pub kernel_name: String,
    pub block_dim: u64,
    pub args_size: u64,
    pub args: Vec<u8>,
}

#[derive(Debug)]
pub struct OmModel {
    pub path: PathBuf,
    pub model_name: String,
    pub soc_version: String,
    pub memory_size: u64,
    pub weight_size: u64,
    pub zero_copy_memory_size: u64,
    pub base_addr: u64,
    pub weight_addr: u64,
    pub stream_num: u64,
    pub event_num: u64,
    pub label_num: u64,
    pub weights_file_offset: u64,
    pub weights_file_size: u64,
    pub inputs: Vec<TensorInfo>,
    pub outputs: Vec<TensorInfo>,
    pub code_image: Vec<u8>,
    pub kernels: HashMap<String, KernelImage>,
    pub total_tasks: usize,
    pub task_type_counts: BTreeMap<u64, usize>,
    pub preamble_tasks: Vec<KernelTask>,
    pub gears: Vec<Vec<KernelTask>>,
    pub static_tasks: Vec<KernelTask>,
}

impl OmModel {
    pub fn total_mem_size(&self) -> u64 {
        self.weight_addr.saturating_sub(self.base_addr).saturating_add(self.weight_size)
    }

    pub fn task_type_summary(&self) -> String {
        let parts: Vec<String> = self.task_type_counts.iter().map(|(k, v)| format!("{k}: {v}")).collect();
        format!("{{{}}}", parts.join(", "))
    }
}

// ---------------------------------------------------------------------------
// Protobuf wire format
// ---------------------------------------------------------------------------

fn read_varint(buf: &[u8], pos: &mut usize) -> Result<u64> {
    let mut res: u64 = 0;
    let mut shift: u32 = 0;
    loop {
        let b = *buf
            .get(*pos)
            .ok_or_else(|| OmError(format!("truncated varint at byte {}", *pos)))?;
        *pos += 1;
        if shift >= 64 {
            return Err(OmError(format!("varint exceeds 64 bits near byte {pos}")));
        }
        res |= ((b & 0x7F) as u64) << shift;
        if b & 0x80 == 0 {
            return Ok(res);
        }
        shift += 7;
    }
}

#[derive(Debug, Clone, Copy)]
enum PbValue<'a> {
    Varint(u64),
    Bytes(&'a [u8]),
}

impl<'a> PbValue<'a> {
    fn as_varint(self) -> Option<u64> {
        match self {
            PbValue::Varint(v) => Some(v),
            PbValue::Bytes(_) => None,
        }
    }

    fn as_bytes(self) -> Option<&'a [u8]> {
        match self {
            PbValue::Bytes(b) => Some(b),
            PbValue::Varint(_) => None,
        }
    }
}

struct PbIter<'a> {
    buf: &'a [u8],
    pos: usize,
    failed: bool,
}

impl<'a> PbIter<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0, failed: false }
    }

    fn take_fixed(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self
            .pos
            .checked_add(n)
            .ok_or_else(|| OmError("protobuf length overflow".into()))?;
        if end > self.buf.len() {
            return Err(OmError(format!("truncated fixed{n} field at byte {}", self.pos)));
        }
        let s = &self.buf[self.pos..end];
        self.pos = end;
        Ok(s)
    }

    fn next_inner(&mut self) -> Result<PbField<'a>> {
        let tag = read_varint(self.buf, &mut self.pos)?;
        let number = (tag >> 3) as u32;
        let wire_type = (tag & 7) as u32;
        let value = match wire_type {
            0 => PbValue::Varint(read_varint(self.buf, &mut self.pos)?),
            1 => PbValue::Bytes(self.take_fixed(8)?),
            2 => {
                let len_u64 = read_varint(self.buf, &mut self.pos)?;
                let len = usize::try_from(len_u64)
                    .map_err(|_| OmError("protobuf length does not fit usize".into()))?;
                PbValue::Bytes(self.take_fixed(len)?)
            }
            5 => PbValue::Bytes(self.take_fixed(4)?),
            other => return Err(OmError(format!("unsupported protobuf wire type {other} at {}", self.pos))),
        };
        Ok(PbField { number, wire_type, value })
    }
}

#[derive(Debug, Clone, Copy)]
struct PbField<'a> {
    number: u32,
    wire_type: u32,
    value: PbValue<'a>,
}

impl<'a> Iterator for PbIter<'a> {
    type Item = Result<PbField<'a>>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.failed || self.pos >= self.buf.len() {
            return None;
        }
        match self.next_inner() {
            Ok(f) => Some(Ok(f)),
            Err(e) => {
                self.failed = true;
                Some(Err(e))
            }
        }
    }
}

fn decode_packed_varints(buf: &[u8]) -> Result<Vec<u64>> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos < buf.len() {
        out.push(read_varint(buf, &mut pos)?);
    }
    Ok(out)
}

fn signed64(v: u64) -> i64 {
    v as i64
}

fn lossy_str(buf: &[u8]) -> String {
    String::from_utf8_lossy(buf).into_owned()
}

// ---------------------------------------------------------------------------
// Protobuf message helpers (ModelDef / AttrDef / GraphDef / OpDef / TensorDesc)
// ---------------------------------------------------------------------------

fn parse_tensor_desc(buf: &[u8]) -> Result<(String, Vec<i64>)> {
    let mut dtype_id: u64 = 1;
    let mut dims: Vec<i64> = Vec::new();
    for field in PbIter::new(buf) {
        let f = field?;
        match (f.number, f.wire_type) {
            (2, 0) => dtype_id = f.value.as_varint().unwrap_or(1),
            (3, 2) => {
                if let Some(shape) = f.value.as_bytes() {
                    for sf in PbIter::new(shape) {
                        let sf = sf?;
                        if sf.number != 1 {
                            continue;
                        }
                        if sf.wire_type == 0 {
                            if let Some(v) = sf.value.as_varint() {
                                dims.push(signed64(v));
                            }
                        } else if sf.wire_type == 2 {
                            if let Some(packed) = sf.value.as_bytes() {
                                for x in decode_packed_varints(packed)? {
                                    dims.push(signed64(x));
                                }
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
    Ok((dtype_name(dtype_id), dims))
}

enum AttrVal {
    Str(String),
    Int(u64),
}

impl AttrVal {
    fn to_u64(&self, default: u64) -> u64 {
        match self {
            AttrVal::Int(v) => *v,
            AttrVal::Str(s) => s.parse::<u64>().unwrap_or(default),
        }
    }

    fn to_display(&self) -> String {
        match self {
            AttrVal::Int(v) => v.to_string(),
            AttrVal::Str(s) => s.clone(),
        }
    }
}

fn parse_attr_def(buf: &[u8]) -> Result<Option<(String, AttrVal)>> {
    let mut key: Option<String> = None;
    let mut av: Option<AttrVal> = None;
    for field in PbIter::new(buf) {
        let f = field?;
        match (f.number, f.wire_type) {
            (1, 2) => {
                if let Some(b) = f.value.as_bytes() {
                    key = Some(lossy_str(b));
                }
            }
            (2, 2) => {
                if let Some(inner) = f.value.as_bytes() {
                    for sf in PbIter::new(inner) {
                        let sf = sf?;
                        if sf.number == 2 && sf.wire_type == 2 {
                            if let Some(b) = sf.value.as_bytes() {
                                av = Some(AttrVal::Str(lossy_str(b)));
                            }
                        } else if sf.number == 3 && sf.wire_type == 0 {
                            if let Some(v) = sf.value.as_varint() {
                                av = Some(AttrVal::Int(v));
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
    Ok(match (key, av) {
        (Some(k), Some(v)) => Some((k, v)),
        _ => None,
    })
}

struct OpIo {
    name: String,
    otype: String,
    in_offs: Vec<u64>,
    out_offs: Vec<u64>,
    in_descs: Vec<(String, Vec<i64>)>,
    out_descs: Vec<(String, Vec<i64>)>,
}

fn parse_op_def(buf: &[u8]) -> Result<OpIo> {
    let mut io = OpIo {
        name: String::new(),
        otype: String::new(),
        in_offs: Vec::new(),
        out_offs: Vec::new(),
        in_descs: Vec::new(),
        out_descs: Vec::new(),
    };
    for field in PbIter::new(buf) {
        let f = field?;
        match (f.number, f.wire_type) {
            (1, 2) => io.name = lossy_str(f.value.as_bytes().unwrap_or_default()),
            (2, 2) => io.otype = lossy_str(f.value.as_bytes().unwrap_or_default()),
            (28, 0) => {
                if let Some(v) = f.value.as_varint() {
                    io.in_offs.push(v);
                }
            }
            (28, 2) => {
                if let Some(p) = f.value.as_bytes() {
                    io.in_offs.extend(decode_packed_varints(p)?);
                }
            }
            (29, 0) => {
                if let Some(v) = f.value.as_varint() {
                    io.out_offs.push(v);
                }
            }
            (29, 2) => {
                if let Some(p) = f.value.as_bytes() {
                    io.out_offs.extend(decode_packed_varints(p)?);
                }
            }
            (33, 2) => {
                if let Some(b) = f.value.as_bytes() {
                    io.in_descs.push(parse_tensor_desc(b)?);
                }
            }
            (34, 2) => {
                if let Some(b) = f.value.as_bytes() {
                    io.out_descs.push(parse_tensor_desc(b)?);
                }
            }
            _ => {}
        }
    }
    Ok(io)
}

fn parse_graph_io(graph: &[u8], inputs: &mut Vec<TensorInfo>, outputs: &mut Vec<TensorInfo>) -> Result<()> {
    for field in PbIter::new(graph) {
        let f = field?;
        if f.number != 6 || f.wire_type != 2 {
            continue;
        }
        let Some(op_bytes) = f.value.as_bytes() else { continue };
        let io = parse_op_def(op_bytes)?;
        if io.otype == "Data" && !io.out_offs.is_empty() && !io.out_descs.is_empty() {
            inputs.push(TensorInfo {
                name: io.name,
                offset: io.out_offs[0],
                dtype: io.out_descs[0].0.clone(),
                shape: io.out_descs[0].1.clone(),
            });
        } else if io.otype == "NetOutput" {
            for (idx, (off, (dt, sh))) in io.in_offs.iter().zip(io.in_descs.iter()).enumerate() {
                outputs.push(TensorInfo {
                    name: format!("output_{idx}"),
                    offset: *off,
                    dtype: dt.clone(),
                    shape: sh.clone(),
                });
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// TASK_INFO -> TaskDef / KernelDef
// ---------------------------------------------------------------------------

fn parse_kernel_def(buf: &[u8]) -> Result<(String, String, u64, u64, Vec<u8>)> {
    let mut stub = String::new();
    let mut kname = String::new();
    let mut bdim: u64 = 1;
    let mut asz: u64 = 0;
    let mut kargs: Vec<u8> = Vec::new();
    for field in PbIter::new(buf) {
        let f = field?;
        match (f.number, f.wire_type) {
            (10, 2) => stub = lossy_str(f.value.as_bytes().unwrap_or_default()),
            (11, 0) => bdim = f.value.as_varint().unwrap_or(1),
            (12, 0) => asz = f.value.as_varint().unwrap_or(0),
            (13, 2) => kargs = f.value.as_bytes().unwrap_or_default().to_vec(),
            (17, 2) => kname = lossy_str(f.value.as_bytes().unwrap_or_default()),
            _ => {}
        }
    }
    Ok((stub, kname, bdim, asz, kargs))
}

fn parse_task_def(buf: &[u8]) -> Result<(u64, u64, Option<&[u8]>, Option<u64>)> {
    let mut t_type: u64 = 0;
    let mut sid: u64 = 0;
    let mut kspan: Option<&[u8]> = None;
    let mut label_id: Option<u64> = None;
    for field in PbIter::new(buf) {
        let f = field?;
        match (f.number, f.wire_type) {
            (2, 0) => t_type = f.value.as_varint().unwrap_or(0),
            (10, 0) => sid = f.value.as_varint().unwrap_or(0),
            (20, 2) => kspan = f.value.as_bytes(),
            (37, 2) => {
                if let Some(inner) = f.value.as_bytes() {
                    for lf in PbIter::new(inner) {
                        let lf = lf?;
                        if lf.number == 2 && lf.wire_type == 0 {
                            label_id = lf.value.as_varint();
                        }
                    }
                }
            }
            _ => {}
        }
    }
    Ok((t_type, sid, kspan, label_id))
}

enum RawEvent {
    LabelSwitch,
    LabelSet(Option<u64>),
    GotoOrEnd,
    Kernel(KernelTask),
}

fn parse_task_info(task_buf: &[u8]) -> Result<(
    usize,
    BTreeMap<u64, usize>,
    Vec<KernelTask>,
    Vec<Vec<KernelTask>>,
    Vec<KernelTask>,
)> {
    let mut task_type_counts: BTreeMap<u64, usize> = BTreeMap::new();
    let mut raw_events: Vec<RawEvent> = Vec::new();
    let mut tidx: usize = 0;
    let mut has_label_switch = false;

    for field in PbIter::new(task_buf) {
        let f = field?;
        // ModelTaskDef field 10 -> TaskDef
        if f.number != 10 || f.wire_type != 2 {
            continue;
        }
        let Some(tb) = f.value.as_bytes() else { continue };
        let (t_type, sid, kspan, label_id) = parse_task_def(tb)?;
        *task_type_counts.entry(t_type).or_insert(0) += 1;

        if t_type == TASK_LABEL_SWITCH {
            has_label_switch = true;
            raw_events.push(RawEvent::LabelSwitch);
        } else if t_type == TASK_LABEL_SET {
            raw_events.push(RawEvent::LabelSet(label_id));
        } else if t_type == TASK_LABEL_GOTO || t_type == TASK_END_GRAPH {
            raw_events.push(RawEvent::GotoOrEnd);
        } else if t_type == TASK_KERNEL {
            if let Some(ks) = kspan {
                let (stub, kname, bdim, asz, kargs) = parse_kernel_def(ks)?;
                raw_events.push(RawEvent::Kernel(KernelTask {
                    task_index: tidx,
                    stream_id: sid,
                    stub_func: stub,
                    kernel_name: kname,
                    block_dim: bdim,
                    args_size: asz,
                    args: kargs,
                }));
            }
        }
        tidx += 1;
    }

    let mut preamble: Vec<KernelTask> = Vec::new();
    let mut gears: Vec<Vec<KernelTask>> = Vec::new();
    let mut static_tasks: Vec<KernelTask> = Vec::new();

    if has_label_switch {
        let mut in_preamble = true;
        let mut cur_gear: Option<Vec<KernelTask>> = None;
        for ev in raw_events {
            match ev {
                RawEvent::LabelSwitch => in_preamble = false,
                RawEvent::LabelSet(label_id) => {
                    // Python `if cur_gear:` treats an empty list as falsy.
                    if let Some(g) = cur_gear.take() {
                        if !g.is_empty() {
                            gears.push(g);
                        }
                    }
                    // Label 0 at the very end is the merge label before END_GRAPH.
                    // Python `payload != 0` is true for None, so None -> empty gear.
                    cur_gear = if label_id != Some(0) { Some(Vec::new()) } else { None };
                }
                RawEvent::GotoOrEnd => {
                    if let Some(g) = cur_gear.take() {
                        if !g.is_empty() {
                            gears.push(g);
                        }
                    }
                    cur_gear = None;
                }
                RawEvent::Kernel(kt) => {
                    if in_preamble {
                        preamble.push(kt);
                    } else if let Some(g) = cur_gear.as_mut() {
                        g.push(kt);
                    }
                }
            }
        }
        if let Some(g) = cur_gear {
            if !g.is_empty() {
                gears.push(g);
            }
        }
    } else {
        for ev in raw_events {
            if let RawEvent::Kernel(kt) = ev {
                static_tasks.push(kt);
            }
        }
    }

    Ok((tidx, task_type_counts, preamble, gears, static_tasks))
}

// ---------------------------------------------------------------------------
// Little-endian helpers & TBE ELF packing
// ---------------------------------------------------------------------------

fn rd_u16(buf: &[u8], off: usize) -> Result<u16> {
    let end = off.checked_add(2).ok_or_else(|| OmError("offset overflow".into()))?;
    let s = buf.get(off..end).ok_or_else(|| OmError(format!("short read u16 at offset {off}")))?;
    Ok(u16::from_le_bytes([s[0], s[1]]))
}

fn rd_u32(buf: &[u8], off: usize) -> Result<u32> {
    let end = off.checked_add(4).ok_or_else(|| OmError("offset overflow".into()))?;
    let s = buf.get(off..end).ok_or_else(|| OmError(format!("short read u32 at offset {off}")))?;
    Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

fn rd_u64(buf: &[u8], off: usize) -> Result<u64> {
    let end = off.checked_add(8).ok_or_else(|| OmError("offset overflow".into()))?;
    let s = buf.get(off..end).ok_or_else(|| OmError(format!("short read u64 at offset {off}")))?;
    let mut arr = [0u8; 8];
    arr.copy_from_slice(s);
    Ok(u64::from_le_bytes(arr))
}

fn pack_tbe_kernels(tbe_buf: &[u8]) -> Result<(Vec<u8>, HashMap<String, KernelImage>)> {
    let mut code: Vec<u8> = Vec::new();
    let mut kernels: HashMap<String, KernelImage> = HashMap::new();
    let mut pos = 0usize;

    while pos < tbe_buf.len() {
        let magic = rd_u32(tbe_buf, pos)?;
        let nlen = rd_u32(tbe_buf, pos + 4)? as usize;
        let blen = rd_u32(tbe_buf, pos + 8)? as usize;
        pos += 12;
        if magic != TBE_MAGIC {
            return Err(OmError(format!(
                "unexpected TBE kernel magic {magic:#x} at {:#x}",
                pos - 12
            )));
        }
        let name_end = pos.checked_add(nlen).ok_or_else(|| OmError("kernel name length overflow".into()))?;
        let name_bytes = tbe_buf
            .get(pos..name_end)
            .ok_or_else(|| OmError("truncated TBE kernel name".into()))?;
        let name = lossy_str(name_bytes);
        pos = name_end;

        let elf_end = pos.checked_add(blen).ok_or_else(|| OmError("kernel ELF length overflow".into()))?;
        let elf = tbe_buf
            .get(pos..elf_end)
            .ok_or_else(|| OmError("truncated TBE kernel ELF blob".into()))?;
        pos = elf_end;

        if elf.len() < 64 || elf.get(0..4) != Some(b"\x7fELF") {
            return Err(OmError(format!("kernel {name} is not an ELF object")));
        }
        let e_shoff = usize::try_from(rd_u64(elf, 40)?)
            .map_err(|_| OmError("ELF e_shoff overflow".into()))?;
        let e_shentsize = rd_u16(elf, 58)? as usize;
        let e_shnum = rd_u16(elf, 60)? as usize;
        let e_shstrndx = rd_u16(elf, 62)? as usize;
        if e_shnum == 0 || e_shentsize < 64 {
            return Err(OmError(format!("kernel {name} has invalid ELF section header table")));
        }
        let sht_end = e_shoff
            .checked_add(e_shnum.checked_mul(e_shentsize).ok_or_else(|| OmError("SHT size overflow".into()))?)
            .ok_or_else(|| OmError("SHT end overflow".into()))?;
        if sht_end > elf.len() {
            return Err(OmError(format!("kernel {name} section header table out of bounds")));
        }
        let shstr_hdr = e_shoff
            .checked_add(e_shstrndx.checked_mul(e_shentsize).ok_or_else(|| OmError("shstrndx overflow".into()))?)
            .ok_or_else(|| OmError("shstrndx offset overflow".into()))?;
        let shstr_off = usize::try_from(rd_u64(elf, shstr_hdr + 24)?)
            .map_err(|_| OmError("shstr_off overflow".into()))?;
        if shstr_off >= elf.len() {
            return Err(OmError(format!("kernel {name} shstrtab offset out of bounds")));
        }

        let mut alloc_secs: Vec<(u64, usize, usize)> = Vec::new();
        let mut text_addr: usize = 0;
        let mut text_size: usize = 0;
        let mut has_rodata = false;
        let mut max_end: usize = 0;

        for i in 0..e_shnum {
            let so = e_shoff + i * e_shentsize;
            let sh_name = rd_u32(elf, so)? as usize;
            let _sh_type = rd_u32(elf, so + 4)?;
            let sh_flags = rd_u64(elf, so + 8)?;
            let sh_addr = rd_u64(elf, so + 16)?;
            let sh_offset = usize::try_from(rd_u64(elf, so + 24)?)
                .map_err(|_| OmError("sh_offset overflow".into()))?;
            let sh_size = usize::try_from(rd_u64(elf, so + 32)?)
                .map_err(|_| OmError("sh_size overflow".into()))?;
            if sh_flags & 2 == 0 || sh_size == 0 {
                continue; // SHF_ALLOC
            }
            let name_start = shstr_off
                .checked_add(sh_name)
                .ok_or_else(|| OmError("section name offset overflow".into()))?;
            if name_start >= elf.len() {
                return Err(OmError(format!("kernel {name} section name out of bounds")));
            }
            let rel_z = elf[name_start..]
                .iter()
                .position(|&b| b == 0)
                .ok_or_else(|| OmError(format!("kernel {name} unterminated section name")))?;
            let sname = lossy_str(&elf[name_start..name_start + rel_z]);

            let sec_end = sh_addr
                .checked_add(sh_size as u64)
                .ok_or_else(|| OmError("section address overflow".into()))?;
            let sec_end_usize = usize::try_from(sec_end)
                .map_err(|_| OmError("section address does not fit usize".into()))?;
            max_end = max_end.max(sec_end_usize);
            if sname == ".text" {
                text_addr = usize::try_from(sh_addr).map_err(|_| OmError("text_addr overflow".into()))?;
                text_size = sh_size;
            } else if sname.starts_with(".rodata") {
                has_rodata = true;
            }

            let data_end = sh_offset
                .checked_add(sh_size)
                .ok_or_else(|| OmError("section data offset overflow".into()))?;
            if data_end > elf.len() {
                return Err(OmError(format!("kernel {name} section data out of bounds")));
            }
            alloc_secs.push((sh_addr, sh_offset, sh_size));
        }

        // Align each ELF image to 64 bytes.
        let slot_base = code.len().saturating_add(63) & !63;
        if slot_base > code.len() {
            code.resize(slot_base, 0);
        }
        let image_end = slot_base.checked_add(max_end).ok_or_else(|| OmError("code image size overflow".into()))?;
        code.resize(image_end, 0);
        for (sh_addr, sh_offset, sh_size) in alloc_secs {
            let dst = slot_base + usize::try_from(sh_addr).map_err(|_| OmError("sh_addr overflow".into()))?;
            code[dst..dst + sh_size].copy_from_slice(&elf[sh_offset..sh_offset + sh_size]);
        }
        let entry_offset = slot_base.checked_add(text_addr).ok_or_else(|| OmError("entry offset overflow".into()))?;
        kernels.insert(
            name.clone(),
            KernelImage { name, entry_offset, image_size: max_end, text_size, has_rodata },
        );
    }

    // Page-align total code image.
    let rem = code.len() & 4095;
    if rem != 0 {
        code.resize(code.len() + (4096 - rem), 0);
    }
    Ok((code, kernels))
}

// ---------------------------------------------------------------------------
// IMOD container
// ---------------------------------------------------------------------------

fn read_part(
    file: &mut File,
    file_len: u64,
    data_base: u64,
    parts: &HashMap<u64, (u64, u64)>,
    pt: u64,
) -> Result<Vec<u8>> {
    let (off, sz) = parts
        .get(&pt)
        .copied()
        .ok_or_else(|| OmError(format!("missing IMOD partition type {pt}")))?;
    read_region(file, file_len, data_base, off, sz, &format!("partition {pt}"))
}

fn read_region(
    file: &mut File,
    file_len: u64,
    base: u64,
    off: u64,
    sz: u64,
    label: &str,
) -> Result<Vec<u8>> {
    let start = base.checked_add(off).ok_or_else(|| OmError(format!("{label} offset overflow")))?;
    let end = start.checked_add(sz).ok_or_else(|| OmError(format!("{label} size overflow")))?;
    if end > file_len {
        return Err(OmError(format!("{label} extends past EOF ({end} > {file_len})")));
    }
    let len = usize::try_from(sz).map_err(|_| OmError(format!("{label} too large")))?;
    let mut buf = vec![0u8; len];
    file.seek(SeekFrom::Start(start))?;
    file.read_exact(&mut buf).map_err(|e| OmError(format!("short read on {label}: {e}")))?;
    Ok(buf)
}

pub fn parse_om(path: impl AsRef<Path>) -> Result<OmModel> {
    let om_path = path.as_ref().to_path_buf();
    let mut file = File::open(&om_path)
        .map_err(|e| OmError(format!("open {}: {e}", om_path.display())))?;
    let file_len = file.metadata()?.len();
    if file_len < IMOD_HEADER_FIXED {
        return Err(OmError(format!("{}: file smaller than IMOD header", om_path.display())));
    }

    let mut hdr = [0u8; 256];
    file.read_exact(&mut hdr)?;
    if hdr.get(0..4) != Some(b"IMOD") {
        return Err(OmError(format!("{}: not an IMOD .om file (magic={:?})", om_path.display(), &hdr[0..4])));
    }
    let mut np = [0u8; 8];
    file.read_exact(&mut np)?;
    let num_parts = u64::from_le_bytes(np);
    if num_parts > file_len.saturating_sub(IMOD_HEADER_FIXED) / 24 {
        return Err(OmError(format!("implausible IMOD partition count {num_parts}")));
    }

    let mut parts: HashMap<u64, (u64, u64)> = HashMap::new();
    for _ in 0..num_parts {
        let mut rec = [0u8; 24];
        file.read_exact(&mut rec)?;
        let ptype = u64::from_le_bytes(rec[0..8].try_into().unwrap());
        let off = u64::from_le_bytes(rec[8..16].try_into().unwrap());
        let sz = u64::from_le_bytes(rec[16..24].try_into().unwrap());
        parts.insert(ptype, (off, sz));
    }
    let data_base = IMOD_HEADER_FIXED + num_parts * 24;

    let mdef = read_part(&mut file, file_len, data_base, &parts, PART_MODEL_DEF)?;
    let task_buf = read_part(&mut file, file_len, data_base, &parts, PART_TASK_INFO)?;
    let tbe_buf = read_part(&mut file, file_len, data_base, &parts, PART_TBE_KERNELS)?;
    let (w_off, w_sz) = parts.get(&PART_WEIGHTS_DATA).copied().unwrap_or((0, 0));
    let weights_file_offset = data_base.checked_add(w_off).ok_or_else(|| OmError("weights offset overflow".into()))?;
    if weights_file_offset.saturating_add(w_sz) > file_len {
        return Err(OmError("WEIGHTS_DATA extends past EOF".into()));
    }

    // 1. Decode ModelDef attributes + root GraphDef I/O.
    let mut attrs: HashMap<String, AttrVal> = HashMap::new();
    let mut model_name: Option<String> = None;
    let mut root_graph: Option<&[u8]> = None;
    for field in PbIter::new(&mdef) {
        let f = field?;
        if f.number == 1 && f.wire_type == 2 && model_name.is_none() {
            model_name = Some(lossy_str(f.value.as_bytes().unwrap_or_default()));
        } else if f.number == 7 && f.wire_type == 2 && root_graph.is_none() {
            root_graph = f.value.as_bytes();
        } else if f.number == 11 && f.wire_type == 2 {
            if let Some(b) = f.value.as_bytes() {
                if let Some((k, v)) = parse_attr_def(b)? {
                    attrs.insert(k, v);
                }
            }
        }
    }

    let attr_u64 = |k: &str, default: u64| -> u64 {
        attrs.get(k).map(|v| v.to_u64(default)).unwrap_or(default)
    };
    let base_addr = attr_u64("task_gen_base_addr", 0x8000_0000);
    let memory_size = attr_u64("memory_size", 0);
    let weight_size = attr_u64("weight_size", w_sz);
    let weight_addr = attr_u64("task_gen_weight_addr", base_addr.saturating_add(memory_size));
    let zero_copy_memory_size = attr_u64("zero_copy_memory_size", 0);
    let soc_version = attrs
        .get("soc_version")
        .map(|v| v.to_display())
        .unwrap_or_else(|| "unknown".into());
    let stream_num = attr_u64("stream_num", 1);
    let event_num = attr_u64("event_num", 0);
    let label_num = attr_u64("label_num", 0);

    let mut inputs = Vec::new();
    let mut outputs = Vec::new();
    if let Some(g) = root_graph {
        parse_graph_io(g, &mut inputs, &mut outputs)?;
    }

    // 2. Pack all TBE_KERNELS ELFs.
    let (code_image, kernels) = pack_tbe_kernels(&tbe_buf)?;

    // 3. Decode TASK_INFO and split dynamic gears if LABEL_SWITCH is present.
    let (total_tasks, task_type_counts, preamble_tasks, gears, static_tasks) = parse_task_info(&task_buf)?;

    let fallback_name = om_path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let model_name = match model_name {
        Some(n) if !n.is_empty() => n,
        _ => fallback_name,
    };

    Ok(OmModel {
        path: om_path,
        model_name,
        soc_version,
        memory_size,
        weight_size,
        zero_copy_memory_size,
        base_addr,
        weight_addr,
        stream_num,
        event_num,
        label_num,
        weights_file_offset,
        weights_file_size: w_sz,
        inputs,
        outputs,
        code_image,
        kernels,
        total_tasks,
        task_type_counts,
        preamble_tasks,
        gears,
        static_tasks,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn enc_varint(mut x: u64) -> Vec<u8> {
        let mut v = Vec::new();
        loop {
            let b = (x & 0x7F) as u8;
            x >>= 7;
            if x != 0 {
                v.push(b | 0x80);
            } else {
                v.push(b);
                break;
            }
        }
        v
    }

    fn pb_varint(field: u32, val: u64) -> Vec<u8> {
        let mut v = enc_varint((field as u64) << 3);
        v.extend(enc_varint(val));
        v
    }

    fn pb_bytes(field: u32, data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut tag = ((field as u64) << 3) | 2;
        loop {
            let b = (tag & 0x7F) as u8;
            tag >>= 7;
            if tag != 0 {
                out.push(b | 0x80);
            } else {
                out.push(b);
                break;
            }
        }
        let mut len = data.len() as u64;
        loop {
            let b = (len & 0x7F) as u8;
            len >>= 7;
            if len != 0 {
                out.push(b | 0x80);
            } else {
                out.push(b);
                break;
            }
        }
        out.extend_from_slice(data);
        out
    }

    #[test]
    fn varint_and_wire_types() {
        let mut buf = pb_varint(2, 300);
        buf.extend(pb_bytes(3, b"hi"));
        buf.extend(pb_varint(4, u64::MAX));
        let fields: Vec<_> = PbIter::new(&buf).map(|r| r.unwrap()).collect();
        assert_eq!(fields.len(), 3);
        assert_eq!(fields[0].number, 2);
        assert_eq!(fields[0].value.as_varint(), Some(300));
        assert_eq!(fields[1].value.as_bytes(), Some(&b"hi"[..]));
        assert_eq!(fields[2].value.as_varint(), Some(u64::MAX));
    }

    #[test]
    fn tensor_desc_signed_dims_and_dtype() {
        let mut shape = Vec::new();
        // TensorShape field 1 packed dims: [1, -1, 64]
        let mut packed = enc_varint(1);
        packed.extend(enc_varint((-1i64) as u64));
        packed.extend(enc_varint(64));
        shape.extend(pb_bytes(1, &packed));
        let mut desc = pb_varint(2, 2); // DT_FLOAT16
        desc.extend(pb_bytes(3, &shape));
        let (dt, dims) = parse_tensor_desc(&desc).unwrap();
        assert_eq!(dt, "DT_FLOAT16");
        assert_eq!(dims, vec![1, -1, 64]);

        let t = TensorInfo { name: "x".into(), offset: 0, dtype: dt, shape: dims };
        assert_eq!(t.numel(), 0);
        assert_eq!(t.nbytes(), 0);
        assert_eq!(dtype_itemsize("DT_FLOAT"), 4);
        assert_eq!(dtype_name(99), "DT_99");
    }

    #[test]
    fn malformed_protobuf_never_panics() {
        let corpus: Vec<Vec<u8>> = vec![
            vec![0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 1],
            vec![0x0A, 0xFF, 0xFF, 0xFF, 0x0F, 0x01],
            vec![0x0D, 1, 2],
            vec![0x09, 1, 2, 3],
            vec![0x0B], // unsupported wire type 3
            (0..200u32).map(|i| (i as u8).wrapping_mul(37)).collect(),
        ];
        for data in &corpus {
            for len in 0..=data.len() {
                let sub = &data[..len];
                let _ = parse_tensor_desc(sub);
                let _ = parse_kernel_def(sub);
                let _ = parse_task_info(sub);
            }
        }
    }

    fn make_task_entry(t_type: u64, label_id: Option<u64>, with_kernel: bool) -> Vec<u8> {
        let mut task = pb_varint(2, t_type);
        if let Some(lid) = label_id {
            task.extend(pb_bytes(37, &pb_varint(2, lid)));
        }
        if with_kernel {
            let mut kd = pb_bytes(10, b"stub");
            kd.extend(pb_bytes(17, b"kern"));
            kd.extend(pb_varint(11, 1));
            task.extend(pb_bytes(20, &kd));
        }
        pb_bytes(10, &task)
    }

    #[test]
    fn dynamic_gear_splitting_matches_python_semantics() {
        let mut task_buf = Vec::new();
        task_buf.extend(make_task_entry(TASK_KERNEL, None, true)); // preamble
        task_buf.extend(make_task_entry(TASK_LABEL_SWITCH, None, false));
        task_buf.extend(make_task_entry(TASK_LABEL_SET, Some(1), false));
        task_buf.extend(make_task_entry(TASK_KERNEL, None, true));
        task_buf.extend(make_task_entry(TASK_LABEL_GOTO, None, false));
        task_buf.extend(make_task_entry(TASK_LABEL_SET, Some(2), false));
        task_buf.extend(make_task_entry(TASK_KERNEL, None, true));
        task_buf.extend(make_task_entry(TASK_KERNEL, None, true));
        task_buf.extend(make_task_entry(TASK_END_GRAPH, None, false));
        task_buf.extend(make_task_entry(TASK_LABEL_SET, Some(0), false)); // merge label 0

        let (total, _, preamble, gears, static_tasks) = parse_task_info(&task_buf).unwrap();
        assert_eq!(total, 10);
        assert_eq!(preamble.len(), 1);
        assert!(static_tasks.is_empty());
        assert_eq!(gears.len(), 2);
        assert_eq!(gears[0].len(), 1);
        assert_eq!(gears[1].len(), 2);
        // Python tidx advances for every task record (0..=10).
        assert_eq!(gears[0][0].task_index, 3);
        assert_eq!(gears[1][1].task_index, 7);
    }

    #[test]
    fn static_task_split() {
        let mut task_buf = Vec::new();
        task_buf.extend(make_task_entry(TASK_KERNEL, None, true));
        task_buf.extend(make_task_entry(TASK_KERNEL, None, true));
        task_buf.extend(make_task_entry(1, None, false)); // EVENT_RECORD counted in total, not kernels
        let (total, counts, _, gears, static_tasks) = parse_task_info(&task_buf).unwrap();
        assert_eq!(total, 3);
        assert_eq!(counts.get(&TASK_KERNEL), Some(&2));
        assert!(gears.is_empty());
        assert_eq!(static_tasks.len(), 2);
    }
}
